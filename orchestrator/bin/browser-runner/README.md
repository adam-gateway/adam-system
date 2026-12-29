# browser-runner

The service behind [the browser of cloud chats](../../../docs/api/thread-tools-v1/browser.md) ([ADR 0154](../../../docs/architecture/09-architecture-decisions.md)). One service serves every chat. For each chat that browses it keeps a process of [Obscura](https://github.com/h4ckf0r0day/obscura), a headless browser, and speaks to it over its pipes. Its wire is [`orch-browser`](../../crates/browser/README.md).

| Variable, flag | What it is | Default |
|---|---|---|
| `BROWSER_RUNNER_LISTEN`, `--listen` | The address of `POST /v1/call` and `GET /healthz` | `0.0.0.0:8080` |
| `BROWSER_RUNNER_PLACES`, `--places` | Browsers at once, 1 to 32 | 4 |
| `BROWSER_RUNNER_IDLE_SECS`, `--idle-secs` | How long an unused browser is kept | 300 |
| `BROWSER_RUNNER_OBSCURA`, `--obscura` | The program of Obscura | `/obscura` |

`browser-runner install <file>` copies the program there. The chart uses it to run the service in Obscura's own image.

It asks its callers for no credential. Put it where only the orchestrator reaches it, as [the chart](../../../deploy/chart/chat-browser.md) does.

## Why a process for each chat

Obscura's tool server has one set of cookies and tabs in a process, and its `browser_close` keeps the cookies (0.3.0, tried 2026-12-29). So a browser is never handed on: closing it ends the process.

A browser ends when:

- the chat closes it, or nobody uses it for `--idle-secs`;
- a call takes more than 35 seconds, or the process uses more than 400 MiB or 300 seconds of CPU;
- its place is needed. A person has at most two, and a third takes the place of their older one. Another person's goes only after 45 seconds without a call.

## The walls

1. **Obscura** refuses private, loopback, link-local and metadata addresses, also for a name that resolves to one. The service never passes `--stealth` or `--allow-private-network`.
2. **The process** has an empty environment and limits of the kernel.
3. **The pod** has no secret, no token and a read-only disk, and reaches DNS and the public web only.

The processes share one user, so a page that breaks out of Obscura could reach the other browsers of that moment. Give the pod a sandboxed runtime class where your nodes have one.

The log says which tool ran and for how long. It never says an address or what a page held.

## Tests

`cargo test -p browser-runner` starts the real service with a stand-in for Obscura.
