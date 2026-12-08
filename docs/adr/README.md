# Architecture decisions

`just gen` writes this index from the front matter of each record.

| Record | Status | Changed by |
| --- | --- | --- |
| [0001 Shared skills and typed repository governance](0001-shared-skills-and-governance.md) | accepted |  |
| [0002 Enforce a local CodeRabbit review budget](0002-coderabbit-local-review-budget.md) | amended | [0007](0007-reserved-review-capacity.md) |
| [0003 Local shared-skill operations](0003-local-skill-operations.md) | amended | [0012](0012-windows-proofs-in-a-linux-container.md), [0014](0014-per-skill-decision-records.md), [2026-10-07](checked-obligation-manifest.md), [2026-10-13](experimental-skill-maintenance-by-explicit-opt-in.md) |
| [0004 Checked pull request authoring](0004-checked-pull-request-authoring.md) | accepted |  |
| [0005 Native desktop integration assurance](0005-native-desktop-integration-assurance.md) | accepted |  |
| [0006 Global personal issue prerequisite](0006-global-personal-issue-prerequisite.md) | accepted |  |
| [0007 Preserve included review capacity](0007-reserved-review-capacity.md) | amended | [0008](0008-layered-review-capacity.md) |
| [0008 Apply layered review-capacity budgets](0008-layered-review-capacity.md) | amended | [2026-10-13](route-coderabbit-by-current-pr-importance.md) |
| [0009 Public source with native profiles and Rust orchestration](0009-public-native-profiles.md) | accepted |  |
| [0010 Rehearse the native apply and declare every external tool](0010-rehearse-native-application.md) | accepted |  |
| [0011 Run one Git policy on every host](0011-one-git-policy-on-every-host.md) | accepted |  |
| [0012 Run the Kani proofs on Windows in a pinned Linux container](0012-windows-proofs-in-a-linux-container.md) | accepted |  |
| [0013 Mark a PR ready only after every check passes](0013-ready-only-after-passing-checks.md) | accepted |  |
| [0014 Bind tracked skill decisions to each skill revision](0014-per-skill-decision-records.md) | accepted |  |
| [0015 Scope the CodeRabbit owner pause](0015-scoped-coderabbit-pause.md) | amended | [2026-10-13](route-coderabbit-by-current-pr-importance.md), [2026-10-20](keep-workflow-evidence-local.md) |
| [0016 Enforce one writing standard on persisted prose and replies](0016-one-writing-standard.md) | amended | [2026-10-10](persisted-prose-gates.md) |
| [0017 Normalize line endings to LF on every host and agent write](0017-lf-line-endings-everywhere.md) | accepted |  |
| [0018 Turn off persistent agent memory in the native client profiles](0018-agent-memory-off.md) | accepted |  |
| [0019 Recommend the next workflow step from inspected state](0019-state-inspecting-next-action.md) | accepted |  |
| [0020 Require a passing gate on every operating system family before push](0020-os-family-push-evidence.md) | amended | [2026-10-11](profile-evidence-scope.md), [2026-10-11](source-bound-push-validation.md), [2026-10-19](optional-native-verification-before-publication.md), [2026-11-03](per-host-ssh-logins.md) |
| [0021 Check that every agent instruction line has a class](0021-checked-agent-instruction-audit.md) | accepted |  |
| [0022 Refuse installed tools built from stale sources](0022-refuse-tools-built-from-stale-sources.md) | amended | [2026-10-11](source-bound-push-validation.md), [2026-11-03](keep-the-previous-build-running-after-a-failed-reinstall.md) |
| [0023 Give the repository a layout that shows what it manages](0023-repository-layout-and-target-architecture.md) | accepted |  |
| [2026-10-05 Reuse the `gh` login for the remote GitHub tool server](github-mcp-uses-the-github-cli-login.md) | accepted |  |
| [2026-10-06 Report every gate refusal as one structured record](structured-gate-refusals.md) | accepted |  |
| [2026-10-07 Enforce formal obligations and deterministic metrics through one repository manifest](checked-obligation-manifest.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-07 Name new decision records after their decision and place them by date](dated-decision-record-names.md) | accepted |  |
| [2026-10-07 Refuse generic anti-patterns through one catalog of checks](generic-anti-pattern-catalog.md) | accepted |  |
| [2026-10-07 Keep every decision in one pure core crate behind its adapters](pure-decision-core-behind-adapters.md) | accepted |  |
| [2026-10-07 Replay the whole reachable state graph of each finite Quint model](state-graph-replay-of-finite-quint-models.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-07 Require verification in proportion to code shape on every repository](verification-proportional-to-code-shape.md) | amended | [2026-10-20](keep-the-assure-owner-map-out-of-projects.md), [2026-10-22](assurance-follows-change-provenance.md) |
| [2026-10-08 Drop Aeneas extraction for the plan and ordering cores and try Verus next](aeneas-extraction-pilot.md) | accepted |  |
| [2026-10-08 Record rule failures at their execution boundaries](automatic-rule-failure-observations.md) | proposed |  |
| [2026-10-08 Keep bounded harnesses instead of Kani loop contracts for the Git argument scan](bounded-harness-over-kani-loop-contracts.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-08 Bind installed tools to reviewed skills](installed-tools-and-reviewed-skills.md) | proposed |  |
| [2026-10-08 Keep property fuzzing in the fuzz targets instead of bolero](no-bolero-beside-kani.md) | accepted |  |
| [2026-10-08 Generate repository artifacts from checked metadata](repository-metadata-and-generated-artifacts.md) | proposed |  |
| [2026-10-09 Compose the bounded Git argument proofs through a scalar cursor](compose-bounded-git-argument-proofs.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-09 Check review postconditions directly on bounded production calls](direct-bounded-review-postconditions.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-09 Bind incident prevention to exact records and committed evidence](incident-dispositions-bind-exact-records.md) | accepted |  |
| [2026-10-09 Optimize checked MIR for the pinned Kani verifier](optimize-checked-kani-mir.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-09 Preserve source witnesses under checked Kani MIR](preserve-kani-source-covers.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-09 Validate skill catalogs before planning](validated-skill-plan-inputs.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-10 Retain applied profile drift as advisory evidence](advisory-applied-profile-observations.md) | accepted |  |
| [2026-10-10 Isolate code gates and retain native provisioning checks](isolated-code-and-native-host-gates.md) | amended | [2026-10-10](advisory-applied-profile-observations.md) |
| [2026-10-10 Check prose before persistence](persisted-prose-gates.md) | accepted |  |
| [2026-10-11 Read GitHub credentials without mise shims](github-credentials-without-mise-shims.md) | proposed |  |
| [2026-10-11 Preserve tool versions during application](preserve-tool-versions-during-apply.md) | proposed |  |
| [2026-10-11 Bind profile evidence to repositories that own the profile runtime](profile-evidence-scope.md) | proposed |  |
| [2026-10-11 Start mise installations without mise shims](shim-free-mise-installation.md) | proposed |  |
| [2026-10-11 Push the candidate its gates already verified](source-bound-push-validation.md) | amended | [2026-10-12](local-proof-campaigns-on-mac.md), [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-12 Keep fixed processor budgets beside Mac proof campaigns](fixed-cpu-budgets-beside-mac-proof-campaigns.md) | amended | [2026-10-13](local-mutation-and-scoped-ci-proofs.md), [2026-10-19](native-verification-with-lightweight-ci.md) |
| [2026-10-12 Run local proof campaigns on Mac and keep Linux CI](local-proof-campaigns-on-mac.md) | amended | [2026-10-12](fixed-cpu-budgets-beside-mac-proof-campaigns.md), [2026-10-19](native-verification-with-lightweight-ci.md), [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-12 Classify native failures from delivery signals before output replays](native-failure-signals-before-output-replays.md) | proposed |  |
| [2026-10-12 Recover native PATH before constructing candidate environments](native-path-before-candidate-environments.md) | proposed |  |
| [2026-10-12 Persist remote execution ownership before submission](persist-remote-execution-ownership.md) | proposed |  |
| [2026-10-12 Bind acquisition plans to pinned inputs and reusable material identities](pinned-acquisition-plans-and-content-addressed-materials.md) | proposed |  |
| [2026-10-13 Admit native work from a complete resource plan](admit-native-work-from-a-complete-resource-plan.md) | proposed |  |
| [2026-10-13 Assess a pinned mutation engine before adoption](assess-pinned-mutation-engine-before-adoption.md) | proposed |  |
| [2026-10-13 Authenticate issue context at edit and integration boundaries](authenticate-issue-context-at-edit-and-integration-boundaries.md) | amended | [2026-10-20](keep-workflow-evidence-local.md), [2026-11-03](carry-issue-contexts-through-leased-restacks.md) |
| [2026-10-13 Bind private verifier phase evidence](bind-private-verifier-phase-evidence.md) | proposed |  |
| [2026-10-13 Enable experimental skill maintenance only through explicit local opt-in](experimental-skill-maintenance-by-explicit-opt-in.md) | accepted |  |
| [2026-10-13 Keep local issue authority separate from remote publication](keep-local-issue-authority-separate-from-remote-publication.md) | amended | [2026-10-26](import-unborn-artifacts-after-same-issue-selections.md) |
| [2026-10-13 Keep mutation testing local while CI verifies its declared proof campaign](local-mutation-and-scoped-ci-proofs.md) | amended | [2026-10-19](native-verification-with-lightweight-ci.md) |
| [2026-10-13 Protect local host candidate execution](protect-local-host-candidate-execution.md) | proposed |  |
| [2026-10-13 Run Renovate through a process from the same source build](renovate-behind-a-source-matched-process.md) | proposed |  |
| [2026-10-13 Require every fixed proof partition in hosted CI](require-every-fixed-proof-partition-in-hosted-ci.md) | superseded | [2026-10-19](native-verification-with-lightweight-ci.md) |
| [2026-10-13 Retain Miri sysroots with fresh interpretation](retain-miri-sysroots-with-fresh-interpretation.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-13 Route CodeRabbit by current PR importance](route-coderabbit-by-current-pr-importance.md) | amended | [2026-10-20](keep-workflow-evidence-local.md), [2026-10-26](require-pr-review-by-repository-policy.md) |
| [2026-10-13 Speak fixed development events through an optional desktop queue](speak-fixed-development-events-through-an-optional-desktop-queue.md) | amended | [2026-10-14](report-optional-notification-failures-with-fixed-warnings.md) |
| [2026-10-13 Validate Renovate reports before classifying freshness](validated-renovate-reports.md) | proposed |  |
| [2026-10-14 Partition Cargo artifacts by physical source root](partition-cargo-artifacts-by-physical-source-root.md) | proposed |  |
| [2026-10-14 Report optional notification failures with fixed warnings](report-optional-notification-failures-with-fixed-warnings.md) | proposed |  |
| [2026-10-15 Prove portable component scans with erased witnesses](prove-portable-component-scans-with-erased-witnesses.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-16 Evaluate fixed parser domains before symbolic selection](finite-shell-parser-ctfe.md) | amended | [2026-10-20](proof-verdicts-never-depend-on-time.md) |
| [2026-10-17 Run spoken Git commands in the matching policy companion](isolate-spoken-git-in-the-matching-companion.md) | proposed |  |
| [2026-10-19 Bind inherited Renovate Cargo records to committed workspace metadata](cargo-workspace-renovate-bindings.md) | proposed |  |
| [2026-10-19 Make native verification authoritative and keep hosted CI lightweight](native-verification-with-lightweight-ci.md) | amended | [2026-10-19](optional-native-verification-before-publication.md), [2026-10-20](gate-pull-requests-that-skip-local-hooks.md), [2026-10-22](run-heavy-verification-at-the-release-gate.md) |
| [2026-10-19 Make native verification optional before publication](optional-native-verification-before-publication.md) | amended | [2026-10-20](gate-pull-requests-that-skip-local-hooks.md), [2026-10-22](run-heavy-verification-at-the-release-gate.md) |
| [2026-10-19 Repository owner assessments for bot pull requests](repository-owner-assessments-for-bot-pull-requests.md) | proposed |  |
| [2026-10-20 Admit Git operations that lose no owner work](admit-tool-owned-and-throwaway-git-operations.md) | accepted |  |
| [2026-10-20 Gate pull requests that skip the local hooks](gate-pull-requests-that-skip-local-hooks.md) | accepted |  |
| [2026-10-20 Keep parallel worktrees independent](keep-parallel-worktrees-independent.md) | amended | [2026-10-20](leave-the-cargo-target-to-each-workspace.md) |
| [2026-10-20 Keep the assure owner map out of projects](keep-the-assure-owner-map-out-of-projects.md) | accepted |  |
| [2026-10-20 Keep workflow evidence on the owner's machines](keep-workflow-evidence-local.md) | amended | [2026-10-26](require-pr-review-by-repository-policy.md) |
| [2026-10-20 Leave the Cargo target to each workspace](leave-the-cargo-target-to-each-workspace.md) | accepted |  |
| [2026-10-20 Proof verdicts never depend on time](proof-verdicts-never-depend-on-time.md) | accepted |  |
| [2026-10-20 Keep every managed behavior the same on every host](same-behavior-on-every-host.md) | accepted |  |
| [2026-10-21 Apply from the configured source and replace tools atomically](apply-from-the-configured-source-and-replace-tools-atomically.md) | proposed |  |
| [2026-10-21 Attest initial local artifacts before forward issue work](attest-initial-local-artifacts-before-forward-issue-work.md) | proposed |  |
| [2026-10-21 Check the owner's reply language at Stop](check-owner-reply-language-at-stop.md) | proposed |  |
| [2026-10-21 Keep hosts on the merged main](keep-hosts-on-the-merged-main.md) | accepted |  |
| [2026-10-21 Deliver purpose-scoped credentials through workload identities](purpose-scoped-doppler-workload-identities.md) | accepted |  |
| [2026-10-21 Run unbounded verifiers in limited containers](run-unbounded-verifiers-in-limited-containers.md) | proposed |  |
| [2026-10-21 Sign through the password manager agent](sign-through-the-password-manager-agent.md) | accepted |  |
| [2026-10-22 Assurance follows change provenance](assurance-follows-change-provenance.md) | proposed |  |
| [2026-10-22 Decide PR independence from merge results](decide-pr-independence-from-merge-results.md) | proposed |  |
| [2026-10-22 First push requires an empty remote advertisement](first-push-requires-an-empty-remote-advertisement.md) | accepted |  |
| [2026-10-22 Lint agent writes and script invocations through one runtime](lint-agent-writes-and-script-invocations.md) | amended | [2026-10-29](check-agent-written-comments-at-write-time.md) |
| [2026-10-22 Run heavy verification at the release gate](run-heavy-verification-at-the-release-gate.md) | accepted |  |
| [2026-10-22 Scope a legacy bypass to one script invocation](script-scoped-legacy-bypass.md) | accepted |  |
| [2026-10-22 Make one stack the unit of open work and merge it through a merge queue](stack-first-pull-requests-through-a-merge-queue.md) | amended | [2026-10-23](keep-independent-work-reasons-owner-local.md), [2026-11-02](carry-assessments-through-base-update-merges.md) |
| [2026-10-23 Bind answer evidence to the current request and draft](bind-answer-evidence-to-the-current-request-and-draft.md) | proposed |  |
| [2026-10-23 Keep independent work reasons in owner-local state](keep-independent-work-reasons-owner-local.md) | accepted |  |
| [2026-10-23 Limit merge queues to organization-owned repositories](limit-merge-queues-to-organization-repositories.md) | accepted |  |
| [2026-10-23 Link issues with repository owner authority](link-issues-with-repository-owner-authority.md) | accepted |  |
| [2026-10-23 Parse three languages before copyediting](parse-three-languages-before-copyediting.md) | proposed |  |
| [2026-10-23 Resolve SSH agents at use time](resolve-ssh-agents-at-use-time.md) | proposed |  |
| [2026-10-24 Bind copyedit decisions to exact reports](bind-copyedit-decisions-to-exact-reports.md) | proposed |  |
| [2026-10-24 Enforce shared house style before answer evidence](enforce-shared-house-style-before-answer-evidence.md) | accepted |  |
| [2026-10-24 Prefer the supported native Windows sandbox](prefer-native-windows-sandbox.md) | proposed |  |
| [2026-10-24 Preserve shell argument source spellings](preserve-shell-argument-source-spellings.md) | proposed |  |
| [2026-10-24 Preserve reviewed repository license assets](preserved-repository-license-assets.md) | proposed |  |
| [2026-10-24 Use plan delimiters as proposal context](use-plan-delimiters-as-proposal-context.md) | proposed |  |
| [2026-10-25 Bind text dependency projection to native byte proofs](bind-text-dependency-projection-to-native-byte-proofs.md) | proposed |  |
| [2026-10-25 Compose native campaign arithmetic with Lean ceiling proofs](compose-native-campaign-arithmetic-with-lean-ceiling-proofs.md) | proposed |  |
| [2026-10-25 Hold mutation campaign temporary ownership](hold-mutation-campaign-temporary-ownership.md) | proposed |  |
| [2026-10-25 Resolve script inspection from invocation directories](resolve-script-inspection-from-invocation-directories.md) | proposed |  |
| [2026-10-25 Verify CI pin readers from the offered source](verify-ci-pin-readers-from-offered-source.md) | proposed |  |
| [2026-10-26 Identify originless checkouts in the owner map](identify-originless-checkouts-in-the-owner-map.md) | accepted |  |
| [2026-10-26 Import unborn artifacts after same-issue selections](import-unborn-artifacts-after-same-issue-selections.md) | proposed |  |
| [2026-10-26 Require PR review by repository policy](require-pr-review-by-repository-policy.md) | proposed |  |
| [2026-10-29 Check agent-written comments at write time](check-agent-written-comments-at-write-time.md) | proposed |  |
| [2026-10-29 Compare agent stops with request snapshots](compare-agent-stops-with-request-snapshots.md) | proposed |  |
| [2026-10-30 Bind official tarballs to verified update records](bind-official-tarballs-to-verified-update-records.md) | proposed |  |
| [2026-11-02 Carry assessments through base update merges that keep the hunks](carry-assessments-through-base-update-merges.md) | accepted |  |
| [2026-11-03 Carry issue contexts through leased restacks](carry-issue-contexts-through-leased-restacks.md) | accepted |  |
| [2026-11-03 Keep the previous build running after a failed reinstall](keep-the-previous-build-running-after-a-failed-reinstall.md) | accepted |  |
| [2026-11-03 Give each generated SSH host its own login](per-host-ssh-logins.md) | accepted |  |
| [2026-11-04 Draw personal PRs and issues as monochrome D2 images](draw-personal-prs-and-issues-as-monochrome-d2-images.md) | superseded | [2026-11-07](attach-figures-without-storage-branches.md) |
| [2026-11-04 Preserve active tools behind managed guards](preserve-active-tools-behind-managed-guards.md) | proposed |  |
| [2026-11-04 Require no CLI review for high PRs](require-no-cli-review-for-high-prs.md) | accepted |  |
| [2026-11-05 Route desktop decisions through macOS guidance](route-desktop-decisions-through-macos-guidance.md) | accepted |  |
| [2026-11-06 Admit configuration by unchanged executable tokens](admit-configuration-by-unchanged-executable-tokens.md) | proposed |  |
| [2026-11-06 Classify Rust modules by every declaration](classify-rust-modules-by-every-declaration.md) | proposed |  |
| [2026-11-06 Keep project checks authoritative in agent sessions](keep-project-checks-authoritative-in-agent-sessions.md) | proposed |  |
| [2026-11-06 Read source-bound verifier receipts](read-source-bound-verifier-receipts.md) | proposed |  |
| [2026-11-06 Enforce concise architecture decision records](require-evidence-before-accepting-architecture-decisions.md) | proposed |  |
| [2026-11-06 Require verification results before implementation completion](require-verification-results-before-implementation-completion.md) | deprecated |  |
| [2026-11-06 Verify preserved upstream before reusing findings](verify-preserved-upstream-before-reusing-findings.md) | proposed |  |
| [2026-11-07 Attach figures without storage branches](attach-figures-without-storage-branches.md) | accepted |  |
| [2026-11-07 Authorize verified figure retirement](authorize-verified-figure-retirement.md) | accepted |  |
| [2026-11-07 Capture reusable knowledge as shared skills](capture-reusable-knowledge-as-shared-skills.md) | accepted |  |
| [2026-11-07 Confirm verification with a short reason](confirm-verification-with-a-short-reason.md) | proposed |  |
| [2026-11-07 Require applicable recommendations](require-applicable-recommendations.md) | proposed |  |
| [2026-11-08 Scope contribution exceptions to upstream sources](scope-contribution-exceptions-to-upstream-sources.md) | proposed |  |
| [2026-11-08 Sync stored credentials to protected GitHub environments](sync-stored-credentials-to-protected-github-environments.md) | proposed |  |
| [2026-11-09 Bind tool lookups to discovery metadata](bind-http-tool-lookups-to-discovery-metadata.md) | proposed |  |
| [2026-11-09 Use automatic CodeRabbit reviews without command generation](use-automatic-coderabbit-reviews-without-command-generation.md) | accepted |  |
| [2026-11-09 Use CodeRabbit without importance opt-outs](use-coderabbit-without-importance-opt-outs.md) | accepted |  |
| [2026-11-10 Bind official tarballs to npm workspace lockfiles](bind-official-tarballs-to-npm-workspace-lockfiles.md) | proposed |  |
| [2026-11-10 Honor explicit merges during optional review pauses](honor-explicit-merges-during-optional-review-pauses.md) | amended | [2026-11-13](merge-after-coderabbit-review-limits.md) |
| [2026-11-13 Merge after CodeRabbit review limits](merge-after-coderabbit-review-limits.md) | accepted |  |
| [2026-11-15 Use Alacritty for the Windows terminal](alacritty-for-windows-terminal.md) | accepted |  |
| [2026-11-16 Bound repository-relative upstream archives](bound-repository-relative-upstream-archives.md) | proposed |  |
| [2026-12-08 Keep dirty paths selected across local selections](keep-dirty-paths-selected-across-local-selections.md) | proposed |  |
| [2026-12-08 Run heavy verifiers only on explicit invocation](run-heavy-verifiers-only-on-explicit-invocation.md) | accepted |  |
