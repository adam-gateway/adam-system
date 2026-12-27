# orch-commands

The port for quick commands ([ADR 0143](../../../docs/architecture/09-architecture-decisions.md)): one shell command over a few files, and what came of it. [`orch-surface-thread-tools`](../surface-thread-tools/README.md) offers it to agents as [`bash`](../../../docs/api/thread-tools-v1/bash.md). [`command-runner`](../../bin/command-runner/README.md) is the service behind it.

| Item | What it is |
|---|---|
| `CommandRunner` | The trait: `run(Job)` answers `Done` or a `RunError` |
| `Job`, `WorkFile` | The command, and the files it finds in its working directory |
| `Done` | Exit code, output, why it was stopped, the files it made and those left out |
| `RunError` | `Busy`, `Unreachable`, `Refused`, `BadAnswer`. In none of them did a command answer |
| `Done::checked` | Holds an answer to the limits. Every adapter over a wire calls it, because the answer is untrusted |

A command that fails is a `Done` with its exit code, not an error.

These types are also the JSON of `POST /v1/run`. The limits are constants beside them. Both sides ship in one image, so the wire has no version of its own.

## Features

- `http`: `HttpRunner`, the adapter over `POST /v1/run`. It follows no redirect and uses no proxy.
- `testkit`: `FakeRunner`, and `conformance`, which every adapter passes.

## Tests

`cargo test -p orch-commands`
