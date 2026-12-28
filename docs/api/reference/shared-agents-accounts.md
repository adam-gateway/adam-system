# Agents of an account

[Index](../reference.md). How a cloud agent of an account of several members is opened to them: [the contract](../shared-cloud-agents-v1/accounts.md).

A person's own cloud agents. Off unless the deployment sets `cloudAgents`. A form carries up to 1000 skills. Each has a `name`, a `description` and a `text`. The offer says the limits, and [the configuration page](../config/platform/cloud-agents.md) says the rules.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `getCloudAgentSharing` | query | Says which members of the person's account use their cloud agent. | `id`: `String` | `CloudAgentSharing` |
| `shareCloudAgent` | mutation | Opens the person's cloud agent to everyone of their account, or to chosen members. | `id`: `String`, `body`: `CloudAgentSharing` | `CloudAgentSharing` |
