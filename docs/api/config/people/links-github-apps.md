# links: an App of the person's own

```yaml
links:
  githubApps:
    connectPage: https://chat.example.com/connect/github
    returnUrl: https://chat.example.com/connect/github/done
```

The person gets a GitHub App of their own. The [platform](../platform/provisioner-keys.md) makes it and keeps its key, so the orchestrator holds no token and needs no `secrets`. The section needs `provisioner` and goes without [`links.github`](links.md).

| Key | Type |
|---|---|
| `links.githubApps.connectPage` | `https` address of the client's page that posts the manifest, no query or fragment |
| `links.githubApps.returnUrl` | the same shape; the platform's `githubApp.returnUrl`, exactly, and the `redirectUri` of `startGithubLink` |

The [procedures](links-procedures.md) are the same, with these differences:

- `authorizeUrl` is `connectPage` with a fragment: base64url of `{"postUrl", "manifest"}`. The page posts `manifest` as a form field to `postUrl`. GitHub sends the browser to `returnUrl` with `code` and `state`.
- For a person who has an App, `authorizeUrl` is GitHub's page where they install it and choose repositories.
- `id` is the App's id, and `login` the account that owns it.
- `revokedAtGitHub` is always `false`: the platform removes the key, and the person deletes the App on GitHub.
- No agent can lease a token: `person.agents.<id>.leaseKey` needs `links.github`.

```mermaid
sequenceDiagram
    accTitle: A person connects GitHub through an App of their own
    participant P as Person's browser
    participant O as Orchestrator
    participant L as Platform
    participant G as GitHub
    P->>O: startGithubLink(redirectUri)
    O->>L: POST /v1/github-apps/flows {person}
    L-->>O: postUrl, manifest
    O-->>P: authorizeUrl = connectPage#…
    P->>G: form post: manifest
    G-->>P: returnUrl?code&state
    P->>O: completeGithubLink(code, state)
    O->>L: POST /v1/github-apps/flows/complete
    L->>G: exchange the code for the key
    L-->>O: App id, owner, install page
```

```mermaid
stateDiagram-v2
    accTitle: The states of the link
    [*] --> unlinked
    unlinked --> linked: completeGithubLink
    unlinked --> unlinked: 404 unknown_flow, 422 authorization_refused
    linked --> unlinked: deleteGithubLink
    note right of linked: needs_relink is never reached here
```

Code: `orchestrator/crates/provisioner-platform/src/github_links.rs`.
