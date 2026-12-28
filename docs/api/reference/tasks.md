# Tasks

[Index](../reference.md). Work with a list of triggers: [the contract](../tasks-v1.md).

A person's tasks: work with a list of triggers. Off unless the deployment sets `keyPledges.tasks`; see [tasks](../tasks-v1.md).

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `listTasks` | query | Lists the person's tasks, and the schedules made before there were tasks. | none | `TaskList` |
| `createTask` | mutation | Makes a task, once the person signed a limit for exactly it. | `body`: `PutTaskRequest` | `Task` |
| `getTask` | query | Reads one task and its last 50 runs. | `taskId`: `String` | `TaskWithRuns` |
| `updateTask` | mutation | Puts another task in the place of one, once the person signed a limit for it. | `taskId`: `String`, `body`: `PutTaskRequest` | `Task` |
| `deleteTask` | mutation | Deletes one task. Its chats stay. | `taskId`: `String` | `NoContent` (`{}`) |
| `runTask` | mutation | Starts a run now, and answers its chat. | `taskId`: `String` | `TaskStarted` |
