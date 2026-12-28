# Answer ratings

A person can give an answer a thumb up or a thumb down, in one press. To say what is wrong, and send the texts, there are [answer reports](answer-reports.md).

## What a rating holds

| Member | Meaning |
|---|---|
| `messageId` | the answer, by the stream's id |
| `thumb` | `up` or `down` |

The orchestrator also keeps the model that wrote the answer, which the thread's log says, and the time. A rating holds no text and names no person.

| Procedure | Answer |
|---|---|
| `rateAnswer` | 200, the rating now. The last press counts. A body with no `thumb` takes the rating off. |
| `listAnswerRatings` | 200, the rated answers of a thread. |

| Refusal | When |
|---|---|
| 404 | a thread that is not the caller's, or a message that is no answer of it |
| 400 | an unknown `thumb` |

## What happens to a rating

- Erasing the thread erases its ratings. A fork, an export and a shared link carry none.
- A service may read [the counts by model](answer-ratings/service.md), and nothing else.
