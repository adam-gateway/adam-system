# People of a project

[Index](../reference.md). Who is in a project, and how they join: [the contract](../shared-projects-v1.md).

Chats, agents and documents several people use. Not built: every procedure answers 404 `projects_off`.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `listProjectPeople` | query | Lists the people of a project, never an e-mail. | `projectId`: `Uuid` | `ProjectPerson[]` |
| `setProjectRole` | mutation | Makes a person a manager or a member. | `projectId`: `Uuid`, `personId`: `Uuid`, `body`: `SetProjectRoleRequest` | `ProjectPerson` |
| `removeProjectPerson` | mutation | Removes a person, or leaves the project. | `projectId`: `Uuid`, `personId`: `Uuid` | `NoContent` (`{}`) |
| `listProjectInvitations` | query | Lists the invitations, never who accepted. | `projectId`: `Uuid` | `ProjectInvitation[]` |
| `createProjectInvitation` | mutation | Makes an invitation; its code is shown once. | `projectId`: `Uuid`, `body`: `CreateProjectInvitationRequest` | `ProjectInvitationIssued` |
| `revokeProjectInvitation` | mutation | Ends an open invitation. | `projectId`: `Uuid`, `invitationId`: `Uuid` | `NoContent` (`{}`) |
| `previewProjectInvitation` | query | Reads what an invitation is to, and joins nothing. | `body`: `PreviewProjectInvitationRequest` | `ProjectInvitationPreview` |
| `acceptProjectInvitation` | mutation | Joins the project of a code. | `body`: `AcceptProjectInvitationRequest` | `Project` |
