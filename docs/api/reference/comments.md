# Comments

[Index](../reference.md).

## Comments and pins

Notes on a thread's messages, and the messages it keeps pinned.

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `createComment` | mutation | Writes a comment, or a reply, on a message of a thread. | `threadId`: `Uuid`, `body`: `CommentInput` | `Comment` |
| `listComments` | query | Lists the comments of a thread, oldest first, open or resolved. | `threadId`: `Uuid`, `cursor?`: `String`, `state?`: `CommentState` | `CommentPage` |
| `resolveComment` | mutation | Closes or opens again a whole thread of comments. | `threadId`: `Uuid`, `commentId`: `Uuid`, `body`: `ResolveCommentRequest` | `Comment` |
| `deleteComment` | mutation | Deletes a comment for good, and with a root its replies. | `threadId`: `Uuid`, `commentId`: `Uuid` | `NoContent` (`{}`) |
| `pinMessage` | mutation | Pins or unpins a message of a thread, or a comment (at most 20). | `threadId`: `Uuid`, `messageId`: `String`, `body`: `PinRequest` | `PinnedMessage` |
| `listPins` | query | Lists the pins of a thread, in the order they were made. | `threadId`: `Uuid` | `Pin[]` |

## Answer ratings

A thumb on an answer, no text: [ratings](../answer-ratings.md).

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `rateAnswer` | mutation | Gives an answer a thumb up or down, or takes it off. | `threadId`: `Uuid`, `messageId`: `String`, `body`: `RateAnswerRequest` | `AnswerRating` |
| `listAnswerRatings` | query | Lists the rated answers of a thread. | `threadId`: `Uuid` | `AnswerRating[]` |
