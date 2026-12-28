# API keys for chats in the chart

`orchestrator.keyPledges` lets [API keys into a person's chats](../../docs/api/config/people/key-pledges.md). Empty by default, and then nothing is written and no key is let in.

| Value | Meaning |
|---|---|
| `gateway.url` | The model gateway's internal listener, `http` or `https` |
| `gateway.audience` | The gateway's own `identity.signedAgents.audience` |
| `gateway.caFile` | Optional. A file that an entry of `orchestrator.provisioner.caBundles` mounts |
| `schedules` | `true`: a schedule needs [a signed limit](../../docs/api/config/people/key-pledges-unattended.md). Default `false` |
| `githubEvents` | `true`: a signed limit pays for what a GitHub App's events start. Default `false` |
| `tasks` | `true`: people make [tasks](../../docs/api/tasks-v1.md), and `POST /webhooks/tasks/` takes signed calls. Default `false` |

It needs `orchestrator.leaf.enabled`, `auth.mode` `edge` or `jwt_or_edge`, and with `jwt_or_edge` also `auth.userClaim: sub`.

Turn it on only when every replica runs an image that knows the key: an older image exits with 78. Set it up on the gateway and its ledger first, and let the edge pass keys last.

Layer `tests/bff-only.values.yaml`, `tests/edge-stamp.values.yaml` and `tests/key-pledges.values.yaml` to try it.
