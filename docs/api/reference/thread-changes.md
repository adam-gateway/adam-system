# Thread changes

[Index](../reference.md). What a client that keeps threads asks: [the contract](../thread-changes-v1.md).

Threads, what a person does to them, and search.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `listThreadChanges` | query | Says which threads changed or went since a cursor. | `cursor?`: `String`, `limit?`: `Int`, `branches?`: `BranchesFilter` | `ThreadChanges` |
| `checkRemovedThreads` | query | Says which of the threads a client kept were deleted, and which went by age. | `body`: `CheckRemovedThreadsRequest` | `RemovedThreads` |
