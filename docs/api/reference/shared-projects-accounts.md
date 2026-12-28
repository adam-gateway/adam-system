# Projects of an account

[Index](../reference.md). How a project of an account of several members is opened to them: [the contract](../shared-projects-v1/accounts.md).

Chats, agents and documents several people use. Not built: every procedure answers 404 `projects_off`.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `enterAccountProjects` | mutation | Lets the person into every project everyone of their account opens, and lists the ones they are in. | `body`: `EnterAccountProjectsRequest` | `Project[]` |
| `shareProject` | mutation | Says which members of its account open a project. | `projectId`: `Uuid`, `body`: `ShareProjectRequest` | `Project` |
