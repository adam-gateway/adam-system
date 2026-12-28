# Answer ratings: what a service reads

Part of [answer ratings](../answer-ratings.md). The service of a staff console reads how each model scores, on [the internal listener](../config/listeners/internal-and-agent-listeners.md). It is the service that reads [the answer reports](../answer-reports/service.md), with the same token, `server.internal.reportReader`. Without that token there is no such route.

`GET /internal/answer-ratings` takes `days` (1 to 365, else 30): how far back it counts.

| Member of a model | Meaning |
|---|---|
| `model` | the model's name; absent for the answers whose model the log does not say |
| `up`, `down` | how many answers have that thumb now |

The most rated model is first. The counts name no person, thread or answer. A rating that was taken off, or whose thread was erased, is not counted.

| Answer | Meaning |
|---|---|
| 200 `{"models": []}` | the counts |
| 401 `unauthenticated` | no token, or one nobody holds |
| 404 `not_found` | any other caller of the listener |
| 422 `invalid_days` | a wrong `days`, or another parameter |
| 503, `Retry-After` | the store cannot be reached: ask again |
