# Thread tools: a person's own servers

Part of [attached servers](attached-servers-and-the-relay-slice-8.md).

Built ([ADR 0046](../../architecture/09-architecture-decisions.md), decisions 4 and 5). With `userToolServers.enabled` the relay also serves servers a person added (`POST /api/user-tool-servers`, [`chat.cstack`](../../../orchestrator/schema/chat.cstack)). What differs from attached servers is about trust: the URL is a stranger's, called with the person's credential.

![A call to a person's own server](own-server-flow.svg)

**What is attached.** A person's server has an id `u-` plus ten letters or digits. It attaches with `PUT /api/threads/{threadId}/tools` (or `vymalo.tools` at creation).

- It is accepted when the thread's owner owns it and it is `ready` (connected, permitted, not refused by today's egress lists). Otherwise the answer is **422**.
- `tool_server_needs_auth`: the person has something to do (no key or authorization, an ended one, a disconnection).
- `tool_server_unavailable`: a cause outside them must clear (`tools.user.add` taken away, the egress lists, no credentials kept).
- No code: a server not the owner's, an unknown or malformed id, the feature off. So nothing says whether someone else has that id.
- The 16 per thread count both kinds.
- A fork keeps the servers its new owner owns and detaches the rest in its first events.

[On by themselves](own-servers-by-themselves.md), [on the endpoint](own-servers-endpoint.md), [when a call fails](own-servers-errors.md), [for the agent on a computer](own-servers-computer.md).
