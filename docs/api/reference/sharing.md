# Sharing

[Index](../reference.md).

Sharing a thread by a link that can be revoked, and reading a thread shared with you.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `getAccountSharing` | query | Says what the person's account allows of links to its chats, at most. | none | `AccountSharing` |
| `setAccountSharing` | mutation | Sets it. For the owner and the admins of the account. | `body`: `SetAccountSharingRequest` | `AccountSharing` |
| `shareThread` | mutation | Sets who may read a thread through its link. | `threadId`: `Uuid`, `body`: `ThreadShareRequest` | `ThreadShareLink` |
| `unshareThread` | mutation | Stops sharing a thread. | `threadId`: `Uuid` | `NoContent` (`{}`) |
| `rotateThreadShare` | mutation | Gives a shared thread a new link, which ends the old one. | `threadId`: `Uuid` | `ThreadShareLink` |
| `getSharedThread` | query | Reads a thread that was shared with the signed-in person. | `token`: `String` | `SharedThread` |
