# The start of a cloud agent

[Index](../reference.md). A sleeping agent takes seconds or minutes to start. What the chat says meanwhile: [`vymalo.start`](../agui/schemas/activities.md).

A person's own cloud agents. Off unless the deployment sets `cloudAgents`. A form carries up to 1000 skills. Each has a `name`, a `description` and a `text`. The offer says the limits, and [the configuration page](../config/platform/cloud-agents.md) says the rules.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `wakeCloudAgent` | mutation | Asks a sleeping cloud agent to start, and does not wait for it. | `id`: `String` | `NoContent` (`{}`) |
