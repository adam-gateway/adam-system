# What a schema cannot say

The generated types read and write the REST API's JSON with these exceptions, which a forwarder must know.

- **A member that is absent is written as `null`.** The REST API refuses `null` in some bodies, so drop `null` members before sending a body.
- **A list that may be absent is `Json`.** The schema language has no optional list (`String[]?` does not parse) and a required list fails to read when missing. Such members (`aliases`, `tags`, `audience`, ...) are `Json?`.
- **A union is `Json`:** `handoffApproval`, `place`, the AG-UI events and `RunAgentInput`.
- **`null` and absent are one.** `patchThread` cannot clear `model` or `reasoningEffort` with `null`, as the REST body can.
- **An id that is always a UUID is `Uuid`, a time is `DateTime`.** Compare times as instants: `DateTime` writes a fraction of 3, 6 or 9 digits, and the REST side trims its zeros. An id of another form stays `String`.
- **Names with a dot or hyphen are `String`**, not an enum: `Permission.permission`, `TeamMember.history`.
