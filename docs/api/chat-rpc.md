# The chat API is CrateStack RPC


Since 0.18 the orchestrator serves the chat API **only** as procedures ([ADR 0125](../architecture/09-architecture-decisions.md)),
a hard cutover. The REST paths the pages below name are the handlers behind each procedure, not routes.

- `POST /rpc/procedure.<name>` ([`chat.cstack`](../../orchestrator/schema/chat.cstack)) behind the identity layer;
  `POST /public/rpc/procedure.<name>` ([`public.cstack`](../../orchestrator/schema/public.cstack)), no identity.
- The arguments are one object. Path and query parameters and the headers `promptUserSignature` and `lastEventId` are members
  named as before. The old JSON body is the member `body`. CBOR, JSON, compact keys and packed bodies are served.
- An id that is always a UUID is `Uuid` and a time is `DateTime`. In CBOR a `Uuid` is 16 bytes for a client whose
  `Cratestack-Contract` names today's contract. A client that names an older one gets the text. So does a call without the
  header, for each id that was a `String` before. A malformed id gets a `400` before the handler runs.
- A list says `@share` or `@no_share`: whether the rows of a packed answer may point at a value written before ([`chat.cstack`](../../orchestrator/schema/chat.cstack)).
- An error is `{code, message, details?}`. The old Problem's `code` leads the message (`thread_active: ...`). Its other members (`at`, `offset`, `offered`...) are the `details`.
- `runAgent` and the three connects answer a stream of frames (`application/cbor-seq`, ADR 0118); a refusal before it is its one item.
- Still plain routes: the probes, `/metrics`, the OAuth callback and client metadata, the export, the file upload, the downloads.

Lost: the headers of an answer (`Retry-After`), the status of a success (a success is `200`).
