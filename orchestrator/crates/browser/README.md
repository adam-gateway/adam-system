# orch-browser

The port for the browser of cloud chats ([ADR 0154](../../../docs/architecture/09-architecture-decisions.md)): one call to the headless browser of a chat, and what the page answered. [`orch-surface-thread-tools`](../surface-thread-tools/README.md) offers it to agents as [`browser_*`](../../../docs/api/thread-tools-v1/browser.md). [`browser-runner`](../../bin/browser-runner/README.md) is the service behind it.

| Item | What it is |
|---|---|
| `Browser` | The trait: `call(Call)` answers `Answer` or a `BrowserError` |
| `Tool` | The closed list of tools, with Obscura's names, and the schema and check of their arguments |
| `Call` | Which browser, whose, which tool, with what. The two keys are digests |
| `Answer` | The text, whether the tool failed, a picture |
| `BrowserError` | `Busy`, `NoPage`, `Ended`, `Unreachable`, `Refused`, `BadAnswer` |
| `Answer::checked` | Holds an answer to the limits. Every adapter calls it, because a stranger wrote the page |

These types are also the JSON of `POST /v1/call`. Both sides ship in one image, so the wire has no version of its own.

## Features

- `http`: `HttpBrowser`, the adapter over `POST /v1/call`. It follows no redirect and uses no proxy.
- `testkit`: `FakeBrowser`, and `conformance`, which every adapter passes.

## Tests

`cargo test -p orch-browser`
