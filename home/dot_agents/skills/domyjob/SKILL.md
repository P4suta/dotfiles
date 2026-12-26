---
name: domyjob
description: >-
  Use the personal domyjob client for persistent remote commands and cross-platform project checks.
  Use when a command must run on another machine or survive the client disconnecting.
metadata:
  tools: "tools.toml"
---

# domyjob

Keep this owner-side convenience within the boundary in `formal-assurance`.

The project's [domyjob skill](https://github.com/34dipity/domyjob/blob/main/skills/domyjob/SKILL.md#run-work) holds the current command manual.
Read its "Run work" section locally before operating another machine, then follow `multi-machine` for synchronization and host boundaries.
From the source checkout, run `mise x -- cargo run --locked -p domyjob -- COMMAND` or its verified built binary.
For an installed client, check its version and the relevant `--help`.

Use `run` to send the current checkout as a bounded snapshot, and `on` for a command in the remote home directory.
Pass an explicit program after `--`, and keep the remote command's exit status.
Keep the returned machine and job identity, and resolve an uncertain submission through it instead of retrying as a new job.
Background jobs can have a different login session and credential access from the user's desktop.
Before requesting login or agent changes, follow the [credential-context diagnosis](../multi-machine/references/credential-context.md).
Remote agent dispatch needs its own authorization, beyond remote build permission.
Never bypass domyjob with a raw SSH command when an authorized owner-side operation depends on its snapshot, job identity, or environment boundary.
