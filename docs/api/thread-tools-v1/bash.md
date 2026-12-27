# Thread tools: `bash`

Part of [the tools](the-tools.md). [ADR 0143](../../architecture/09-architecture-decisions.md). Off unless the deployment writes [`commands`](../config/tools/commands.md).

A chat agent with no computer of its own runs one quick shell command over the files of the chat. A simple command takes less than a second.

![How a command runs, and what may become of it](bash-flow.svg)

## Who gets it

`main` only, and only when the agent's live card declares no sandbox. An agent with a computer of its own keeps its own shell. An asked agent and a helper's thread are not offered it. Calling it by name answers `not_main_caller`.

## The call

`{ "command": "unzip -l report.zip" }`, at most 32 KiB, several lines allowed. The answer is text: the output, then what went wrong, the exit code when it is not 0, and what happened to each file. A failing command is an answer, not an error.

- **Files in.** The files people sent and the files agents made are in `/work` under their own names. The newest wins when two share a name. A file with no name is `file-<first 8 digits of its SHA-256>.<ending>`. At most 50 files and 20 MiB; the answer names what had no room.
- **Files out.** Each new or changed file in `/work` becomes a file of the chat: at most 10, of 10 MiB each and 20 MiB in all. Folders are not handed over. `/tmp` is for the rest.
- **Nothing else is kept.** Each call starts afresh.

It has the usual text tools, `jq`, `tar`, `zip`, `unzip` and Python 3.14 with its standard library. Nothing can be installed.

## Limits

| What | Limit |
|---|---|
| One command | 15 seconds; one `python3` 10 seconds |
| Memory of the process | 448 MiB; Python 192 MiB |
| Files written | 64 MiB |
| Output shown | 8 KiB each for output and errors, the middle cut |
| One person | One command at a time, and 5 minutes of running in an hour |
| One orchestrator process | 8 commands at a time |

The hourly count is kept in each orchestrator process, so with several replicas a person can get more.

## What it cannot reach

Commands run in WebAssembly, inside a process with no secret that ends with the command. There is no network, no file of the machine and no other person's file. [`command-runner`](../../../orchestrator/bin/command-runner/README.md) says how each wall is built.

## Refusals

| Code | When |
|---|---|
| `not_main_caller` | An asked agent, a helper, or an agent with a sandbox |
| `invalid` | Not one `command` of 1 byte to 32 KiB |
| `busy` | Another command still runs |
| `over_limit` | The person's 5 minutes are used up |
| `unavailable` | The service does not answer |
