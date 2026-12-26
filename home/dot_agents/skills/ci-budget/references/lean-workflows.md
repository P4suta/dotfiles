# Lean hosted workflows

The project's own check command stays the authority, and hosted CI runs its fast gate plus what only GitHub can observe.
A hosted run that checks nothing never gates a merge, because an automatic merge then trusts nothing.

## Every change

- Run format, lint, type checks, and unit and integration tests on one pinned Linux runner.
- Lint other supported targets by cross-compiling on that runner where the toolchain supports it.
- Expose one required summary job, and keep every other job behind it.
- Trigger on `pull_request` and `merge_group`, and never also on `push` for the same commits.
- Cancel a superseded run of the same ref with `concurrency`.
- Use job timeouts only as safety stops with inconclusive results, and skip jobs a change can't affect with path filters while the summary job still reports.
- Cache dependencies by lockfile digest.
- Upload an artifact only when a person downloads it, and keep it seven days at most.
- Pin actions by commit SHA and let Renovate move them.

Set time limits from successful runs on the intended runner with an empty cache.
Check [cache access for the triggering ref](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#restrictions-for-accessing-a-cache) before relying on a warm run.
Compare the slowest measured step with its limit when dependencies, coverage, or parallelism change.
After a timeout, count completed cases and identify the last confirmed result.
A test name at the end of a parallel log can belong to a case still waiting for a worker.

## The release gate

Heavy checks gate a release, never a commit, push, pull request, ready transition, or merge.
Run them on the exact candidate commit in the candidate verification stage of `release-workflow`, and publish only after they pass.
Use the project's pinned container or documented hosted runner for each one, and follow `formal-assurance` for exploration bounds and incomplete results.

| Check | Release candidate |
| --- | --- |
| Formal proofs | Full proof inventory, model checks, and Miri |
| Fuzzing | Committed corpus replay and configured exploration, with new crashes kept as seeds |
| Mutation testing | Full configured operator set |
| Stress repeats | Configured fixed-count repeats of concurrency and ordering scenarios |
| Benchmarks | Deterministic operation counts, with timings as observations, never verdicts |
| macOS and Windows | Every supported release target |

A developer may run one of these on demand through the same entrypoint when a change needs its answer, and that run gates nothing.
When a change alters rules or data that only one check of the gate reads, run that check alone before the merge if it takes minutes.
A failure late in the gate costs the whole gate again.
Keep CI lean by reusing exact-source evidence, never by requiring the user's hosts.

## A release gate on the user's machine

Only the user's explicit choice for a project moves its release gate from hosted runners to the user's machines.
Keep the gate a command of the project that any machine with the pinned tools can repeat without private configuration.
An unavailable machine leaves the candidate without a result, and the release waits.
Run the whole gate on a clean checkout of the exact candidate, and record the result as a [commit status](https://docs.github.com/en/rest/commits/statuses) of that commit.
Write `pending` at the start, and write `success` only when the checkout still equals the candidate at the end.
The hosted release accepts the status only from the expected account.
It compares the tree of the merge commit with the tree of the candidate, and the archive with the commit.
Hold other merges after a passed gate, because each merge regenerates the version proposal and leaves the result without its candidate.

## A published action

Try a composite action on a hosted runner of every system that its guide names.
The compiler, the search path, and the drive letters of a hosted runner differ from a development machine.
Start the trial only when the action, its program, or its workflow changes.
Print the complete installation log inside a group, because the runner disappears with its files.

## Schedules

Add no `schedule` trigger.
Renovate already runs the periodic work through ordinary pull requests, and those pull requests run the fast gate.
A check of external drift that needs a clock runs weekly at most on one Linux runner, opens an issue on failure, and states its reason in the workflow.

## Dependency updates

An automatic merge requires the fast gate on the update's own pull request.
A toolchain update also updates every fixture and catalog that names the version, or the gate refuses it.
