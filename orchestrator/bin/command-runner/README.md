# command-runner

The service that runs quick commands ([ADR 0143](../../../docs/architecture/09-architecture-decisions.md)) for the [`bash` tool](../../../docs/api/thread-tools-v1/bash.md). It takes one command and a few files, answers once, and keeps nothing. Its wire is [`orch-commands`](../../crates/commands/README.md).

| Variable, flag | What it is | Default |
|---|---|---|
| `COMMAND_RUNNER_LISTEN`, `--listen` | The address of `POST /v1/run` and `GET /healthz` | `0.0.0.0:8080` |
| `COMMAND_RUNNER_PLACES`, `--places` | Commands at once. One more answers 503 | 2 |

It asks its callers for no credential. Put it where only the orchestrator reaches it, with no secret beside it and no way out. [The chart](../../../deploy/chart/commands.md) does that.

## The walls

Treat every command as hostile. Four walls stand one behind the other:

1. **The shell** is [`bashkit`](https://crates.io/crates/bashkit), a bash written in Rust. It starts no program of the machine and sees only files in memory. Its network is not compiled in.
2. **Python** is CPython built for WebAssembly. It reads the same files in memory and has no sockets. `zip` and `unzip` are small Python scripts (`src/tools`).
3. **A process for each command.** The service starts itself again with an empty environment, and the process ends with the command. The kernel limits its memory (448 MiB), CPU time (18 seconds), open files and file size. It is killed after 20 seconds.
4. **The pod**: no secret, no service account token, a read-only disk and no network out.

[The limits of a command](../../../docs/api/thread-tools-v1/bash.md#limits) are constants in `src/shell.rs` and `src/child.rs`.

The log says how long a command took and how it ended. It never says what the command was or answered.

## Tests

`cargo test -p command-runner` starts the real program. It covers the usual tools, files in and out, hostile commands, and commands that are too long or too large.
