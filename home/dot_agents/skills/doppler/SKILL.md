---
name: doppler
description: >-
  Configure and use Doppler through its CLI for local commands, shared project secrets, and GitHub Actions with scoped Service Tokens or an explicitly selected authentication method.
metadata:
  tools: "tools.toml"
---

# Doppler

Use the existing Doppler workplace through its official CLI or API.

## Keep only required authority

Start from the consumer's current authentication method and required authority.
Keep or replace an existing key only when an active consumer still needs it.
Preserve the consumer's selected authentication method.
For new Doppler consumers, use a read-only Service Token limited to one config.
Introduce OIDC only when the user explicitly selects it.
Provider support for workload identity doesn't override the selected operating method.
Treat expired, revoked, unused, and unverified credentials as distinct states.
Never restore a retired token, generate a replacement, or add a fallback just to make a configuration look complete.
For a user-selected token path, keep one protected input, limit provider permissions and lifetime, and pass it only to its consuming step.
Preparation alone needs no active publishing key.
When the user defers key setup, prepare the consumer and input instructions, then leave issuance, registration, and live credential checks for the pre-release gate.
Keep authentication methods explicit and stop on failure instead of switching methods.
Use [credential lifecycle](references/credential-lifecycle.md) when organizing projects, migrating accounts, retiring keys, or configuring signing and publication.

## Find the existing setup

Before diagnosing a missing token, check that the hook can start the Doppler CLI.
From the same directory and environment, compare `mise which doppler` and `mise x -- doppler --version` with the working shell.
Check for [locked mode](https://mise.jdx.dev/configuration/settings.html#locked) when a user tool has no entry in the project lockfile.
Keep required locks in place and scope optional build settings to the build.
Inspect the executable and its version without printing credentials.

Read the repository's Doppler configuration and secret-consuming workflows before changing access.
Identify the project, config, required secret names, and approval boundaries.
Use `mise x -- doppler` when mise manages the CLI.
Capture `doppler me --json` for authentication, and report only workplace metadata and the authentication type, never its `token_preview` field.
Without authentication, let the user run `doppler login` for the intended workplace.
For an explicit `--scope`, pass a resolved absolute directory or the shell's own home-directory syntax.

Inspect project metadata and secret names first:

```bash
mise x -- doppler projects
mise x -- doppler secrets --only-names --project PROJECT --config CONFIG
```

Never fetch secret values for inventory or readiness checks.
Retrieve values only for an explicitly authorized consuming command, and keep them out of the transcript.
Never dump `doppler configure`, use `--print-config`, or print a config's secrets to diagnose authentication.
Credentials and encrypted fallback files under `~/.doppler` stay machine-local and out of dotfiles.

## Run local commands

Select the project and config for the repository directory with `doppler setup --project PROJECT --config CONFIG --no-interactive`.
A committed `doppler.yaml` may hold these non-secret defaults, never an access token.
Run the consuming command through Doppler instead of writing a plaintext `.env` file:

```bash
mise x -- doppler run --project PROJECT --config CONFIG -- COMMAND
```

Use `--only-secrets NAME1,NAME2` when the command needs a subset.
For signing or release verification, add `--no-fallback` so a cached config never hides a failed fetch or a revoked token.

## Import or share credentials

The user manages 1Password, so never access it or ask for its contents.
For an active user-managed credential input, create missing keys as empty values with explanatory notes, configure references, and give direct config links.
Preserve unrelated fields, and make consuming commands reject empty values.
The user fills and saves the prepared fields in Doppler.
Inspect names and access metadata after registration without retrieving values.
When the user authorizes another import source, check required names and nonempty values before writing to the destination.
Use official CLI stdin for a supported transfer.
Keep source values and response bodies private in memory.
Use a maintained Rust adapter when validation or batch transfer requires code.
For uploads on Linux, pipe a selected JSON map through piped stdin to `doppler secrets upload /dev/stdin --silent --project PROJECT --config CONFIG`.
Pass the scoped token through the child environment, never a command argument.
Keep multiline values, compare source and destination privately, and reject missing or conflicting existing fields.
Keep secret values out of chat, command arguments, shell history, logs, and tracked files.

Use cross-project secret references for credentials that many projects share.
Limit each consuming config to its purpose, and import only the fields it needs.
A broken Doppler reference can survive as a literal `${project.config.SECRET}` string, so check required values before use.
Keep project-specific names, credential references, and migration evidence in that repository.
For signing, use `code-signing`.

## Connect CI

Read [GitHub Actions authentication](references/github-actions.md) when configuring or migrating CI.
Use a read-only Service Token for the selected config unless maintaining another existing method or implementing an explicit user choice.
Keep provider credentials and related account identifiers together in Doppler.
For a token-based GitHub consumer, store only its Doppler Service Token in the protected GitHub environment.
Use native GitHub Secrets sync only when the user selects credential mirroring.
Check current plan limits for the chosen design, because identities without a seat charge still count toward limits.
Count the final layout and its temporary migration overlap before creating identities.

See the [official CLI guide](https://docs.doppler.com/docs/cli) and [secret references](https://docs.doppler.com/docs/secrets).
