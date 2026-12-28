# Shared projects

[Index](../reference.md). Not built: [the contract](../shared-projects-v1.md). More: [people](shared-projects-people.md), [chats](shared-projects-chats.md), [pledge](shared-projects-pledge.md), [accounts](shared-projects-accounts.md).

Chats, agents and documents several people use. Not built: every procedure answers 404 `projects_off`.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `listProjects` | query | Lists the shared projects the person is in. | none | `Project[]` |
| `createProject` | mutation | Makes a project; the person is its owner. | `body`: `CreateProjectRequest` | `Project` |
| `getProject` | query | Reads a project as the person sees it. | `projectId`: `Uuid` | `Project` |
| `updateProject` | mutation | Changes a project's name, text or chat memory. | `projectId`: `Uuid`, `body`: `UpdateProjectRequest` | `Project` |
| `deleteProject` | mutation | Deletes a project and all it holds. | `projectId`: `Uuid`, `confirm`: `String` | `NoContent` (`{}`) |
| `getProjectAccess` | query | Says what the person is to a project or a chat of it. | `projectId`: `Uuid`, `threadId?`: `Uuid` | `ProjectAccess` |
| `listProjectAgents` | query | Lists the agents and teams of a project. | `projectId`: `Uuid` | `ProjectAgent[]` |
| `addProjectAgent` | mutation | Adds an agent or a team of the person's own. | `projectId`: `Uuid`, `body`: `AddProjectAgentRequest` | `ProjectAgent` |
| `removeProjectAgent` | mutation | Removes an agent or a team. | `projectId`: `Uuid`, `agentId`: `String` | `NoContent` (`{}`) |
