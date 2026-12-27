# GitHub's events in the chart

With the surface `webhook-github-apps`, the orchestrator takes the events of people's own GitHub Apps at `/github/apps/{hook}/webhook` ([the route](../../docs/api/webhooks/github-apps.md)). Off by default.

| Value | Meaning |
|---|---|
| `orchestrator.surfaces` | Add `webhook-github-apps` |
| `orchestrator.webhooks.githubApps` | The section, written as given ([the keys](../../docs/api/config/agents/mcp-and-webhooks.md)). `openbao.address` (`https`) and `openbao.authRole` are required |
| `orchestrator.webhooks.githubApps.openbao.caFile` | Optional. A file that an entry of `orchestrator.provisioner.caBundles` mounts |
| `networkPolicy.hookCallers` | The pods of the public gateway, each `{ namespace, matchLabels }` |

It needs `orchestrator.provisioner.url`. The pod signs in to OpenBao with the token it already has for the provisioner, so the role takes the audience `orchestrator.provisioner.token.audience`. Give the role [a policy of its own](../../orchestrator/crates/github-apps/docs/openbao-policy.md).

Route only the path `/github/apps/` from the public gateway. A NetworkPolicy sees no path, so the gateway's pods reach the whole port.

**Way back:** take the surface, the section and `hookCallers` out together. GitHub keeps a delivery it could not make, and you can send it again within three days.

Layer `tests/provisioner.values.yaml` and `tests/github-webhooks.values.yaml` to try it.
