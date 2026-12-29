# The browser of cloud chats in the chart

`orchestrator.chatBrowser` gives the agents of chats [the `browser_*` tools](../../docs/api/thread-tools-v1/browser.md). Off by default: no `chatBrowser` key and no pod. It is not the agent `browser` of ADR 0057, which must not serve several people: closing its page keeps the cookies.

| Value | What it is | Default |
|---|---|---|
| `enabled` | Renders `chatBrowser` in the orchestrator's configuration, and the pod `chat-browser` | `false` |
| `places` | Chats that browse at once, 1 to 16 | 4 |
| `idleSecs` | How long an unused browser is kept, 60 to 3600 | 300 |
| `timeoutSecs` | Seconds for one call as a whole, 42 to 50 | 45 |
| `runtimeClassName` | A sandboxed runtime, such as `gvisor`, where the nodes have it | none |
| `obscura.image` | Obscura, by tag and digest. Not below 0.2.7 | 0.3.0 |
| `egressExcept`, `egressExceptV6` | Ranges the pod never reaches | the private ones |
| `resources` | The pod's requests and limits. A CPU and a memory limit are required | 1 CPU, 2Gi |

One pod serves every chat, and there is never a second, because the browsers live in its memory. A restart closes them all, and an agent opens its page again.

The pod is Obscura's image. An init container copies [`browser-runner`](../../orchestrator/bin/browser-runner/README.md) into it from the orchestrator's image. It holds no secret and no service account token. Its NetworkPolicy admits the orchestrator, and lets out DNS and the public web on 80 and 443. So `networkPolicy.enabled` is required, and your cluster must enforce policies. Add your cluster's own ranges to `egressExcept` where they are public.

One browser may take 400Mi. Give the pod 256Mi more than all its places.

An older image exits with 78 on the key. Turn it on when every replica runs an image that knows it.

To turn it off, set `enabled: false`. Nothing is stored. Pictures of pages stay in their chats.
