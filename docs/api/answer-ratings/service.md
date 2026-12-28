# Answer ratings: what a service reads

Part of [answer ratings](../answer-ratings.md). The service of a staff console reads them on [the internal listener](../config/listeners/internal-and-agent-listeners.md), with the token of [the answer reports](../answer-reports/service.md), `server.internal.reportReader`. Without it there are no such routes.

| Route | Answer |
|---|---|
| `GET /internal/answer-ratings` | `{"models": [{"model", "up", "down"}]}`: the thumbs of the last `days` (1 to 365, else 30), the most rated model first |
| `GET /internal/rated-answers` | `{"answers": [...], "next"}`: the answers whose texts are kept, newest first |
| `GET /internal/rated-answers/{id}` | one of them, with `questionText` and `answerText` |

An answer of the list has `id`, `thumb`, `model`, `ratedAt` and `deleteAfter`. The list takes `thumb`, `limit` (1 to 100, else 50) and `after`, the `next` of the page before. `model` is absent when the log does not say it, and `questionText` when the person's message had no words. Nothing names a person or a thread.

| Answer | Meaning |
|---|---|
| 401 `unauthenticated` | no token, or one nobody holds |
| 404 `not_found` | any other caller of the listener |
| 404 `rating_not_found` | no such answer, or its texts are deleted |
| 422 `invalid_days`, `invalid_page` | a wrong parameter |
| 503, `Retry-After` | the store cannot be reached: ask again |
