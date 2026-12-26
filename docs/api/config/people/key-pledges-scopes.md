# keyPledges: what a key may do

Part of [keyPledges](key-pledges.md). The edge stamps the key's id (`x-api-key-id`) and scopes (`x-edge-scope`).

| Scope | Procedures |
|---|---|
| `chats:read` | `listThreads`, `searchThreads`, `getThread`, `getThreadHistory`, `connectThread`, `listThreadArtifacts`, `readArtifact`, `readFile`, `listAgents`, `getAgentCapabilities`, `listMyCloudAgents`, `listSharedCloudAgents` |
| `chats:write` | `runAgent`, `cancelThread`, `uploadFile` |
| `chats:delete` | `deleteThread` |

**Every other call** is 403 `key_forbidden`, a batch included. A new procedure is closed to keys until it is added to this list.

**A key sends words**, alone or with files, in an ordinary chat. A run that asks for a gate, a tier, tool servers, a team, a fork or a temporary chat is 403 `key_forbidden`.

**A key says yes to nothing.** An agent can ask for permission in words. So a message to a chat whose agent works or waits is 409 `key_chat_busy`. Wait for the end, or stop it with `cancelThread`.

**Not there for a key:** private chats and shared projects. It finds none of them.

**At the limit** reading still works.
