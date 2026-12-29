# Every key: chatBrowser

The browser of cloud chats, the [`browser_*` tools](../../thread-tools-v1/browser.md) ([ADR 0154](../../../architecture/09-architecture-decisions.md)). **Off by default**: without the section no agent is given the tools.

| Key | Type, default |
|---|---|
| `chatBrowser.url` | the origin of [`browser-runner`](../../../../orchestrator/bin/browser-runner/README.md), `http(s)://host[:port]`, with no user name, password, path, query or fragment. **Required** |
| `chatBrowser.timeoutSecs` | seconds one call may take as a whole, 42 to 50; `45` |

It needs `thread-tools` in `server.surfaces`, else exit 78. The orchestrator sends the service no credential. Let only the orchestrator reach it, as [the chart](../../../../deploy/chart/chat-browser.md) does.
