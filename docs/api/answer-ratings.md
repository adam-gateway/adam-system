# Answer ratings

A person can give an answer a thumb up or a thumb down, in one press. To say what is wrong, there are [answer reports](answer-reports.md).

## What a rating holds

| Member | Meaning |
|---|---|
| `messageId` | the answer, by the stream's id |
| `thumb` | `up` or `down` |

The orchestrator adds the time and the model that wrote the answer, from the thread's log.

With `shareTexts: true` it also keeps the question and the answer, from the same log. Send it only when the person was told so before the press. The question is the person's own message: one that somebody else wrote is left out.

| Procedure | Answer |
|---|---|
| `rateAnswer` | 200, the rating now. The last press counts. A body with no `thumb` takes the rating off. |
| `listAnswerRatings` | 200, the rated answers of a thread, without texts. |

| Refusal | When |
|---|---|
| 404 | a thread that is not the caller's, or a message that is no answer of it |
| 400 | an unknown `thumb` |

## What happens to a rating

- The texts are deleted after 90 days, and the thumb stays. Another press without `shareTexts` deletes them at once.
- Erasing the thread or the account erases its ratings. A fork, an export and a shared link carry none.
- A service may read [the counts by model and the shared texts](answer-ratings/service.md). Only support staff read these, and each read is audited.
