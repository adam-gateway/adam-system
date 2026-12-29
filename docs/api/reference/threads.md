# Threads

[Index](../reference.md). More: [what changed and what went](thread-changes.md).

Threads, what a person does to them, and search.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `listThreads` | query | Lists the person's threads. | `limit?`: `Int`, `before?`: `Uuid`, `branches?`: `BranchesFilter`, `order?`: `ListOrder`, `archived?`: `ArchivedFilter` | `Thread[]` |
| `listHookThreads` | query | Lists the person's hook threads: the runs that GitHub App webhooks started for them. | `limit?`: `Int`, `before?`: `Uuid` | `Thread[]` |
| `openMainThread` | mutation | Opens the person's one long chat with an agent, made on the first call: the thread flagged `main`. | `agentId`: `String` | `Thread` |
| `getThread` | query | Reads one thread. | `threadId`: `Uuid` | `Thread` |
| `patchThread` | mutation | Changes a thread's title, description, model or reasoning effort. | `threadId`: `Uuid`, `body`: `ThreadPatch` | `Thread` |
| `deleteThread` | mutation | Deletes a thread. | `threadId`: `Uuid` | `NoContent` (`{}`) |
| `arrangeThread` | mutation | Pins, archives or moves a thread in the list. | `threadId`: `Uuid`, `body`: `ThreadArrangement` | `Thread` |
| `putThreadTools` | mutation | Sets the tool servers a thread uses. | `threadId`: `Uuid`, `body`: `ThreadToolsRequest` | `ThreadTools` |
| `cancelThread` | mutation | Cancels the thread's running work. | `threadId`: `Uuid` | `NoContent` (`{}`) |
| `goOnInAccount` | mutation | Goes on now with what a limit of the person's account stopped, once the limit is lifted. | none | `AccountRuns` |
