# Pledge and hand-over

[Index](../reference.md). Who a project counts for: [the contract](../shared-projects-v1.md).

Chats, agents and documents several people use. Not built: every procedure answers 404 `projects_off`.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `getProjectPledge` | query | Reads the owner's signed pledge. | `projectId`: `Uuid` | `ProjectPledge` |
| `putProjectPledge` | mutation | Keeps a new pledge of the owner's. | `projectId`: `Uuid`, `body`: `PutProjectPledgeRequest` | `ProjectPledge` |
| `getProjectUsage` | query | Reads a month's amounts: each person's for the owner, the person's own for others. | `projectId`: `Uuid`, `month?`: `String` | `ProjectUsage` |
| `offerProject` | mutation | Offers the project to one of its people. | `projectId`: `Uuid`, `body`: `OfferProjectRequest` | `Project` |
| `withdrawProjectOffer` | mutation | Takes the offer back. | `projectId`: `Uuid` | `NoContent` (`{}`) |
| `answerProjectOffer` | mutation | Accepts or declines the project. | `projectId`: `Uuid`, `body`: `AnswerProjectOfferRequest` | `Project` |
