---
name: mutation-testing
description: >-
  Use mutation testing to verify that tests detect broken behavior and repair uncovered invariants.
  Use for survivor analysis, assurance gaps, and a project's pinned mutation workflow.
metadata:
  tools: "tools.toml"
---

# Mutation testing

Read the project's mutation configuration and maintained tasks before selecting a run.
Use the project's pinned mutation tool and documented platform runner.
Run affected contracts at the project's required stage or when the user requests a campaign.
The full campaign gates release under the project's release requirements.
Record the native inventory, phase results, and checked source.
Apply the bounded-tool rule in `formal-assurance` through the project's bounded container entrypoint or `dotfiles bounded run` on owner machines.
Run mutations of process supervision in a private PID namespace or a disposable virtual machine with no access to session services.
A timeout or CPU limit alone can't contain a mutation that changes a signal target.
When a test simulates another platform, replace both the operating system calls and the platform selection.
Follow `formal-assurance` for reproducible verdicts and `resource-coordination` before an expensive campaign.
Start with a dry run or changed-contract selection when it answers the question.
A selection of changed lines leaves out an unchanged line whose detection rests on the changed code.
After a change to a query or an algorithm, measure its whole source file, and after a change to a shared fixture, measure the files that the fixture exercises.
When a run reuses the detections of an earlier report, an edit beside a mutant can drop its detection.
List the mutants without one, and measure them before the full campaign.
Give each source file a place in a campaign or a recorded reason for staying outside, and fail the fast gate for a file with neither.
Read [Swift package input isolation](references/isolate-swift-package-inputs.md) when a package tool copies the checkout.

When a mutation engine excludes a candidate before execution, check the exclusion by compiling the literal replacement with the project's compiler.
For a Go control-flow replacement, vary the nearest loop, switch, or select, the target label, and whether the enclosing function requires a return value.
The target of each transfer follows the Go specification's rules for [break](https://go.dev/ref/spec#Break_statements) and [continue](https://go.dev/ref/spec#Continue_statements).

Investigate a surviving mutant's behavior, selected tests, execution result, and mutated source.
Distinguish a missed behavior, an unreachable mutation, a build rejection, a timeout, an infrastructure error, and an operator outside the promised measurement.
Keep a timeout inconclusive, never count it as a killed or surviving mutant.
Reshape a loop whose end depends on the mutated statement, and let a test's own bounded wait fail before the tool's timeout.
Never count an unexecuted or failed campaign as evidence.
Don't build or test the mutated projects in the same checkout during a run, because the build can replace the mutated output and report false survivors.
Discard a run that overlapped such a build.

If a mutant removes a shared step and stalls the program, run a short test of the step before the end-to-end tests.
Check that the short test passes on the original code and fails on the mutant before the time limit.

Keep a mutant that fails to compile inconclusive too, as [the outcomes of cargo-mutants](https://mutants.rs/using-results.html#mutant-outcomes) describe it.
When every mutant of a function fails to compile, plant a defect by hand in each of its rules and require a failing test.
On 2026-12-26, 203 of the 373 mutants of a Rust project failed to compile, and 21 functions had no other mutant.
Defects planted by hand passed every Rust test in three of those functions.
In that campaign, cargo-mutants recognized a result by the type name `Result`, so a function that returned one as `Checked<T>` got no mutant that compiles.

For a real survivor, name the invariant and add the test or stronger representation that detects the broken behavior through the supported API.
When no input distinguishes a survivor from the original, look for redundant code first, and rewrite it so that the mutation disappears or changes the behavior.
For independent validation conditions, test each rejection while the others hold.
A second invalid condition can hide a weakened check.
When every element must be valid, test a collection that mixes valid and invalid elements.
Test every supported variant at its parsing boundary, even when tests already exercise its internal representation.
Give each checker that tests share a defective subject, because a checker that accepts everything passes every test of a correct one.
When a test bounds the cost of a query, give its fixture at least one row in every table that the query joins.
A join can end at an empty table before it reaches the expensive scan, and the test then accepts the slow plan.
Use `systematic-fixes` to close the shared verification gap across related variants, never an assertion tailored to the mutant's text.
Cover failure and cleanup behavior, not only the happy path.
Use `formal-assurance` when a checked property can cover the critical mechanism.
Never add exclusions, blanket ignores, weaker thresholds, or accepted-survivor records to turn a report green.
An excluded operator needs a precise contract-based justification through the project's narrow existing exception mechanism.

Recheck the affected mutation and its family after the fix, then run the relevant project gates.
Record tool versions, source identity, selected operators, configured bounds and seeds, runner configuration, and outcomes.
Finish the authorized assurance work instead of stopping at a survivor list.

Keep owner-side tooling within the boundary in `formal-assurance`.
