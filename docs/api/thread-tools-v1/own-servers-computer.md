# Own servers for the agent on a person's computer

Part of [a person's own servers](a-person-s-own-servers.md).

The agent on a person's computer has no thread here, so nothing is attached. It asks for the servers with the person's own sign-in ([`own_tools.cstack`](../../../orchestrator/schema/chat/own_tools.cstack), ADR 0046, amended 2026-12-30). The credential stays with the orchestrator, which makes the call.

- **`GET /api/user-tools`** lists the tools of every server that is `ready`, 16 servers at most, with their `inputSchema`. A server that does not answer in time is left out.
- **`POST /api/user-tools/call`** calls one: `{name, arguments}`, answered with `{text, isError}`. The lease is taken for this one call.

**Refused:**

- 403 to an API key, and to a person without `tools.user.add`;
- 404 for a server that is not the caller's;
- 422 `tool_server_needs_auth` or `tool_server_unavailable` for one that is not ready.

A call that fails at the server is a 200 with `isError: true`. A lost answer is not repeated: the call may have run.

The app asks the person before each call. The server's words are untrusted input to that agent, as they are here. [An example of each call](../examples/own-tools/calls.json).
