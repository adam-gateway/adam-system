# Chats of a project

[Index](../reference.md). Its chats, and the line that finds them: [the contract](../shared-projects-v1.md).

Chats, agents and documents several people use. Not built: every procedure answers 404 `projects_off`.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `listProjectThreads` | query | Lists the chats the person can read. | `projectId`: `Uuid`, `readers?`: `ProjectReaders`, `cursor?`: `String`, `limit?`: `Int` | `ProjectThreadPage` |
| `createProjectThread` | mutation | Makes an empty chat. | `projectId`: `Uuid`, `body`: `CreateProjectThreadRequest` | `ProjectThread` |
| `copyThreadToProject` | mutation | Copies a thread of the person's own into the project. | `projectId`: `Uuid`, `body`: `CopyThreadToProjectRequest` | `ProjectThread` |
| `openProjectLine` | mutation | Opens the person's private line, which finds chats. | `projectId`: `Uuid` | `ProjectLine` |
| `listProjectProposals` | query | Lists where the line suggested to send words. | `projectId`: `Uuid` | `ProjectProposal[]` |
| `closeProjectProposal` | mutation | Says where the words were sent, or that they were not. | `projectId`: `Uuid`, `proposalId`: `Uuid`, `body`: `CloseProjectProposalRequest` | `ProjectProposal` |
