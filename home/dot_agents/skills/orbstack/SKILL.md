---
name: orbstack
description: >-
  Run containers and Linux machines on the user's Mac through OrbStack, the Docker engine the Mac profile installs.
  Use for Docker or Linux-machine work on macOS, such as the containerized proof gate, not for container work on other hosts.
metadata:
  tools: "tools.toml"
---

# Containers and Linux machines on macOS with OrbStack

OrbStack provides the Docker engine and the `docker` command on the Mac, so container commands from a project run unchanged there.
Confirm with `docker context show` that the active context names `orbstack` before you blame a project for a container failure.
Use the bounded-tool rule in `formal-assurance`: prefer the project's bounded container entrypoint, such as `just proofs`, or use `dotfiles bounded run`.

OrbStack shares the Mac's memory and CPU with the host and with every other agent.
Check running containers and machines with `docker ps` and `orb list` before you start a large build, and follow `resource-coordination` for long proofs, fuzzing, and mutation campaigns.
A container that fills the disk image fills the Mac's disk, so remove only the images and containers your own work created.

Give each temporary container a unique name before [creation](https://docs.docker.com/reference/cli/docker/container/create/) and capture its ID.
If the client stops between creation and startup, check whether the container exists.
For a detached run, read the container's exit code with [`docker wait`](https://docs.docker.com/reference/cli/docker/container/wait/) before cleanup.
With automatic removal, start waiting while the container still runs.
A successful client exit alone leaves the workload's result unknown.
After an interruption, check the exact container ID again and limit cleanup to resources the task created.

Run a local Linux check in an image of the Mac's own architecture first.
Apple silicon runs amd64 images through [Rosetta](https://docs.orbstack.dev/docker/#intel-x86-emulation), and a system call can answer differently there.
With OrbStack 2.2.5 on 2026-12-26, `posix_spawnp` reported success for a missing program under Rosetta, and the child ended with status 127.
The native image of the same Ubuntu release reported the missing file.
Repeat a failure under emulation in a native image before a change to the code.

A Linux machine created with `orb create` shares the Mac's home directory, so a write inside it changes host files.
Deleting a machine, resetting OrbStack, or switching the Docker context away affects every project on the Mac, so do those only after the user approves.
For work on a real Linux host, use `domyjob` on that host instead of an OrbStack machine.

Read `orb --help` and `docker --help` for the installed release, and the [OrbStack documentation](https://docs.orbstack.dev/) for behavior they don't describe.
