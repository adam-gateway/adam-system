# Quick commands in the chart

`orchestrator.commands` gives an agent with no computer of its own [the `bash` tool](../../docs/api/thread-tools-v1/bash.md). Off by default: no `commands` key and no pod.

| Value | What it is | Default |
|---|---|---|
| `enabled` | Renders `commands` in the orchestrator's configuration, and the pod `commands` | `false` |
| `replicas` | How many such pods | 1 |
| `places` | Commands one pod runs at once, 1 to 8 | 2 |
| `timeoutSecs` | Seconds for one call as a whole, 20 to 50 | 40 |
| `resources` | The pod's requests and limits. A CPU and a memory limit are required | 1 CPU, 1Gi |

The pod runs [`command-runner`](../../orchestrator/bin/command-runner/README.md) from the orchestrator's image. It holds no secret and no service account token. Its NetworkPolicy admits the orchestrator and lets nothing out, so `networkPolicy.enabled` is required, and your cluster must enforce policies.

One command may take 448Mi. Give the pod 128Mi more than all its places.

An older image exits with 78 on the key. Turn it on when every replica runs an image that knows it.

To turn it off, set `enabled: false`. Nothing is stored, so there is nothing to undo. Files that commands made stay in their chats.
