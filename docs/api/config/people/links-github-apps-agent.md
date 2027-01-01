# links: an App of one agent's own

With [`links.githubApps`](links-github-apps.md), a cloud agent can have a GitHub App of its own. It acts through that App instead of the person's, so its repositories, name and webhook are its own. Nothing is configured for it. The platform must be 0.27 or later: an older one refuses to begin.

| Procedure | Does |
|---|---|
| `getCloudAgentGithub(id)` | the agent's own link. `unlinked`: it uses the person's, which `listMyLinks` says |
| `startCloudAgentGithub(id, body)` | as `startGithubLink`: `account.link`, ten a minute with it |
| `completeCloudAgentGithub(id, body)` | as `completeGithubLink`, for this agent |
| `deleteCloudAgentGithub(id)` | the agent uses the person's again |

In an account of several members the agent can have a link too. Everyone who may write to the agent works through it. The person's own link never enters such an account: an agent without a link has no GitHub there.

Only the agent's creator has them. For anybody else, a member too, the answer is 404 `cloud_agent_not_found`. GitHub sends the browser to the same `returnUrl`, so the client remembers which agent it began for. `deleteCloudAgent` forgets the agent's App first; when that fails, the agent stays (503).

```mermaid
sequenceDiagram
    accTitle: An agent gets a GitHub App of its own
    participant P as Creator's browser
    participant O as Orchestrator
    participant L as Platform
    P->>O: startCloudAgentGithub(id, redirectUri)
    O->>O: is the agent the caller's?
    O->>L: POST /v1/github-apps/flows {person, kombi}
    L-->>P: authorizeUrl, by way of the orchestrator
    P->>O: completeCloudAgentGithub(id, code, state)
    O->>L: POST /v1/github-apps/flows/complete {person, kombi}
```

```mermaid
stateDiagram-v2
    accTitle: Which App an agent acts as
    [*] --> persons
    persons --> own: completeCloudAgentGithub
    persons --> persons: 404 unknown_flow
    own --> persons: deleteCloudAgentGithub
    own --> [*]: deleteCloudAgent
```

Code: `orchestrator/crates/app/src/app/links.rs`.
