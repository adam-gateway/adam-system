# Tool servers of people in the chart

`orchestrator.userToolServers` renders `userToolServers` of the orchestrator's configuration ([every key](../../docs/api/config/tools/user-tool-servers.md)). Off by default: no such key, and nobody can add a server.

| Value | Renders |
|---|---|
| `enabled` | `enabled: true` |
| `oauth.clientName` | The name a person reads before they consent |
| `oauth.callbackUrl` | Where the browser comes back to. Empty: `https://<host>` plus the fixed path |
| `oauth.clientMetadataUrl` | The address of the client metadata document. Empty: none |
| `egress.allow`, `egress.deny` | Lists of host patterns. Empty: every public host, never a private address |

## Turn it on

1. Turn on `orchestrator.userSecrets`, or an OpenBao store. Without one, people can only add servers that need no sign-in.
2. Give the permission `tools.user.add` to a role in `auth.roles`. No role holds it by default.
3. Let `GET /api/user-tool-servers/oauth/callback` of the callback's host reach the orchestrator with no sign-in. The chart's own edge does not do it. Send this exact path and nothing else.
4. Let the orchestrator reach the internet on port 443.
5. Set `enabled: true`.

To turn it off, set `enabled: false`. Every call to a person's server stops at once, and what people added stays stored.

An image or a chart from before this value does not know it. Take it out before you go back to one.

Layer `tests/user-secrets.values.yaml` and `tests/user-tool-servers.values.yaml` to try it.
