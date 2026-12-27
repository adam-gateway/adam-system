# Every key: commands

Quick commands, the [`bash` tool](../../thread-tools-v1/bash.md) ([ADR 0143](../../../architecture/09-architecture-decisions.md)). **Off by default**: without the section no agent is given the tool.

| Key | Type, default |
|---|---|
| `commands.url` | the origin of [`command-runner`](../../../../orchestrator/bin/command-runner/README.md), `http(s)://host[:port]`, with no user name, password, path, query or fragment. **Required** |
| `commands.timeoutSecs` | seconds one call may take as a whole, its files included, 20 to 50; `40` |

It needs `thread-tools` in `server.surfaces`, else exit 78. The orchestrator sends the service no credential. Let only the orchestrator reach it, as [the chart](../../../../deploy/chart/commands.md) does.
