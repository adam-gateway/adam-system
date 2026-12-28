# Shared projects in an account of several members

Part of [Shared projects (v1)](../shared-projects-v1.md). It needs [`auth.accounts`](../config/sign-in/edge-stamp.md) (ADR 0149).

A project that a person makes while they act for an account belongs to that account.

- **The account pays.** The signed prompt of each message names it, and the message counts for its writer. The project has no pledge and is never paused.
- **Its members are let in without a code.** The owner or a manager calls `shareProject`:

| `openTo` | Who opens the project |
|---|---|
| `everyone` | All members of the account, and who joins it later |
| `chosen` | The people of the call, the owner and the caller. A manager cannot leave another manager out (403 `forbidden`) |

- **A member comes in by asking for the list.** `enterAccountProjects` lets the caller into every project that is open to everyone and answers all of theirs. Call it in place of `listProjects`.
- **People know each other.** `listProjectPeople` answers a `userId` there.
- It holds at most 100 people. Who is no longer among them is refused at their next call, and what they run there stops.
- When its owner's account is erased, the project stays with the manager who is in it longest, else with the member. With nobody else in it, it goes.

`shareProject` does not ask whether a person belongs to the account. The edge does, at every request, so the row of a stranger opens nothing.
