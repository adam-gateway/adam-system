# Every key: keyPledges

API keys in a person's chats ([ADR 0141](../../../architecture/09-architecture-decisions.md)). The identity provider makes a key, and the edge checks it at every request. **Absent is off**: no key is let in, and `putKeyPledge` answers 404 `key_pledges_off`.

| Key | Meaning |
|---|---|
| `gateway.url` | **required**. The model gateway's internal listener, an `http` or `https` URL with a host and no user name, password, query or fragment |
| `gateway.audience` | **required**. The gateway's own `identity.signedAgents.audience` |
| `gateway.caFile` | PEM certificates the gateway's certificate is checked against, besides the system's roots. Read at start |
| `schedules` | `true`: [a schedule needs a signed limit](key-pledges-unattended.md), which pays for its runs. Default `false` |
| `githubEvents` | `true`: a signed limit for a person's GitHub App pays for the runs its events start. Default `false` |
| `tasks` | `true`: people make [tasks](../../tasks-v1.md), each with a signed limit, and `POST /webhooks/tasks/` takes signed calls. Default `false` |

It needs `auth.mode` `edge` or `jwt_or_edge`, people named by their `sub`, and `leaf.source`, which signs every call.

- [What a key may do](key-pledges-scopes.md)
- [What the person signs](key-pledges-statement.md)
- [Work that starts while the person is away](key-pledges-unattended.md)

Turn it on when every replica runs this version, and after the gateway. The edge passes keys last.

```yaml
auth: { mode: edge }
keyPledges:
  gateway:
    url: https://gateway.internal:8443
    audience: https://gateway.internal
```
