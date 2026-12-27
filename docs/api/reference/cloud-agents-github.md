# An agent's GitHub

[Index](../reference.md).

A GitHub link of one cloud agent's own, used instead of the person's. Only the agent's creator has these calls.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `getCloudAgentGithub` | query | Reads the GitHub link a cloud agent has of its own. Without one it uses the person's. | `id`: `String` | `AccountLinkView` |
| `startCloudAgentGithub` | mutation | Starts a GitHub link of one cloud agent's own and returns the URL to send its creator to. | `id`: `String`, `body`: `StartGithubLinkRequest` | `StartedGithubLink` |
| `completeCloudAgentGithub` | mutation | Finishes the agent's own link with the code and state GitHub sent the browser back with. | `id`: `String`, `body`: `CompleteGithubLinkRequest` | `AccountLinkView` |
| `deleteCloudAgentGithub` | mutation | Removes the agent's own link. It uses the person's again. | `id`: `String` | `DeletedGithubLink` |
